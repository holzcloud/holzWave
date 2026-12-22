// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! What the engine writes back to the program: query replies and paste.
//!
//! Replies come out of `take_replies` and the shell writes them to the PTY. Program-controlled replies are bounded
//! (a program must not grow memory by flooding queries); user-controlled bytes (paste) are never dropped. Every
//! expectation was measured on the pinned libghostty revision.
#![cfg(feature = "ghostty")]
// These tests start `/bin/sh`, `/bin/bash` or `/bin/cat`, which a Windows host does not have. Plan 04's
// `core/tests/conpty.rs` is their Windows counterpart.
#![cfg(unix)]

mod common;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use common::{ascii, engine};
use holzwave_core::engine::PasteOutcome;
use holzwave_core::pane::{PaneEvent, PaneHandle, PaneSpec, REPLY_BACKLOG};
use holzwave_core::pty::Pty;
use holzwave_core::TerminalEngine;

/// Feed `input` and return what the engine wants written to the PTY, as readable ASCII.
fn reply_to(e: &mut impl TerminalEngine, input: &[u8]) -> String {
    e.feed(input);
    ascii(&e.take_replies())
}

#[test]
fn device_and_status_queries_are_answered() {
    let rows: &[(&str, &[u8], &str)] = &[
        ("cursor position", b"\x1b[6n", r"\x1b[1;1R"),
        ("device status", b"\x1b[5n", r"\x1b[0n"),
        ("DA1", b"\x1b[c", r"\x1b[?62;22c"),
        ("DA2", b"\x1b[>c", r"\x1b[>1;0;0c"),
        ("DA3", b"\x1b[=c", r"\x1bP!|00000000\x1b\\"),
        ("DECRQM wraparound", b"\x1b[?7$p", r"\x1b[?7;1$y"),
        ("XTVERSION", b"\x1b[>q", r"\x1bP>|libghostty\x1b\\"),
        ("kitty keyboard query", b"\x1b[?u", r"\x1b[?0u"),
        ("DECRQSS SGR", b"\x1bP$qm\x1b\\", r"\x1bP1$r0m\x1b\\"),
    ];
    let mut wrong = Vec::new();
    for (name, query, expected) in rows {
        let mut e = engine(80, 24);
        let got = reply_to(&mut e, query);
        if got != *expected {
            wrong.push(format!("{name}: expected {expected}, got {got}"));
        }
    }
    assert!(wrong.is_empty(), "rows that differ:\n{}", wrong.join("\n"));
}

/// The queries that libghostty-vt 1.1.0 started to answer and that `engine_parity.rs` holds no golden for.
const MORE_ANSWERED_QUERIES: &[(&str, &[u8], &str)] = &[
    ("macro space", b"\x1b[?62n", r"\x1b[0*{"),
    ("memory checksum", b"\x1b[?63;7n", r"\x1bP7!~0000\x1b\\"),
    ("data integrity", b"\x1b[?75n", r"\x1b[?70n"),
    ("multiple sessions", b"\x1b[?85n", r"\x1b[?83n"),
    ("DECRQSS XTQMODKEYS", b"\x1bP$q>4m\x1b\\", r"\x1bP1$r>4;1m\x1b\\"),
];

// libghostty-vt 1.1.0 answers these status reports and the DECRQSS form of XTQMODKEYS instead of ignoring them.
#[test]
fn the_further_status_queries_get_fixed_replies() {
    let mut wrong = Vec::new();
    for (name, query, expected) in MORE_ANSWERED_QUERIES {
        let got = reply_to(&mut engine(80, 24), query);
        if got != *expected {
            wrong.push(format!("{name}: expected {expected}, got {got}"));
        }
    }
    assert!(wrong.is_empty(), "rows that differ:\n{}", wrong.join("\n"));
}

#[test]
fn a_flood_of_newly_answered_queries_stays_within_64_kib_of_whole_replies() {
    let in_the_goldens: [&[u8]; 6] =
        [b"\x1b[?4m", b"\x1b[?15n", b"\x1b[?25n", b"\x1b[?26n", b"\x1b[?55n", b"\x1b[?56n"];
    for query in MORE_ANSWERED_QUERIES.iter().map(|row| row.1).chain(in_the_goldens) {
        let mut e = engine(80, 24);
        e.feed(query);
        let one = e.take_replies();
        assert!(!one.is_empty(), "no reply to {}", ascii(query));

        // Enough queries for twice the cap.
        e.feed(&query.repeat(2 * 64 * 1024 / one.len()));
        let replies = e.take_replies();
        assert!(replies.len() <= 64 * 1024, "{}: kept {} bytes", ascii(query), replies.len());
        assert!(replies.len() + one.len() > 64 * 1024, "{}: the cap was not reached", ascii(query));
        assert!(replies.chunks(one.len()).all(|reply| reply == one), "{}: a reply was cut", ascii(query));
    }
}

#[test]
fn the_memory_checksum_reply_stays_short_for_any_request_number() {
    // The one new reply that repeats something the program sent: its request number.
    let got = engine_reply_bytes(b"\x1b[?63;99999999999999999999n");
    assert!(got.len() <= b"\x1bP65535!~0000\x1b\\".len(), "{}", ascii(&got));
}

/// What a fresh engine writes back after `input`, as bytes.
fn engine_reply_bytes(input: &[u8]) -> Vec<u8> {
    let mut e = engine(80, 24);
    e.feed(input);
    e.take_replies()
}

#[test]
fn the_cursor_position_report_follows_the_cursor() {
    let mut e = engine(80, 24);
    e.feed(b"abc\r\n  xy");
    assert_eq!(reply_to(&mut e, b"\x1b[6n"), r"\x1b[2;5R");
}

#[test]
fn size_reports_carry_the_cell_dimensions() {
    let mut e = engine(80, 24);
    e.resize(80, 24, (8, 17)).unwrap();
    assert_eq!(reply_to(&mut e, b"\x1b[18t"), r"\x1b[8;24;80t");
    assert_eq!(reply_to(&mut e, b"\x1b[14t"), r"\x1b[4;408;640t");
    assert_eq!(reply_to(&mut e, b"\x1b[16t"), r"\x1b[6;17;8t");
}

#[test]
fn size_reports_follow_a_resize() {
    let mut e = engine(80, 24);
    e.resize(100, 30, (9, 20)).unwrap();
    assert_eq!(reply_to(&mut e, b"\x1b[18t"), r"\x1b[8;30;100t");
    assert_eq!(reply_to(&mut e, b"\x1b[14t"), r"\x1b[4;600;900t");
}

#[test]
fn a_flood_of_queries_cannot_grow_the_reply_buffer_past_64_kib() {
    const CAP: usize = 64 * 1024;
    // XTVERSION is a 4 byte query with a 16 byte reply: 20 000 of them ask for 320 000 bytes.
    let query = b"\x1b[>q".repeat(20_000);
    let mut e = engine(80, 24);
    e.feed(&query);
    let replies = e.take_replies();
    assert!(replies.len() <= CAP, "kept {} bytes", replies.len());
    assert!(!replies.is_empty(), "the first replies are kept");
    // Whole replies only: a cut-off sequence would corrupt the next thing the program reads.
    assert_eq!(replies.len() % 16, 0, "a reply was cut in the middle");
    assert!(replies.starts_with(b"\x1bP>|libghostty\x1b\\"));

    // The buffer is drained and the engine keeps working.
    assert_eq!(reply_to(&mut e, b"\x1b[5n"), r"\x1b[0n");
}

#[test]
fn undrained_floods_stay_bounded_across_feeds() {
    let query = b"\x1b[>q".repeat(5_000);
    let mut e = engine(80, 24);
    for _ in 0..20 {
        e.feed(&query);
    }
    assert!(e.take_replies().len() <= 64 * 1024);
}

/// One query for each class of reply the engine writes: a CSI, a DCS, an OSC and an APC reply.
const REPLY_CLASSES: [(&str, &[u8], &[u8]); 4] = [
    ("CSI", b"\x1b[5n", b"\x1b["),
    ("DCS", b"\x1b[>q", b"\x1bP"),
    ("OSC", b"\x1b]4;1;?\x07", b"\x1b]"),
    ("APC", b"\x1b_Ga=q,i=1\x1b\\", b"\x1b_"),
];

/// The 64 KiB bound is on every class of reply, not on the one that the first test happened to flood: a flood of 200 000
/// bytes of queries, and a flood that nobody drains across feeds, leaves at most 64 KiB of whole replies, and the engine
/// answers a fresh query after the drain.
#[test]
fn every_class_of_reply_stays_inside_the_cap_in_whole_replies() {
    const CAP: usize = 64 * 1024;
    for (class, query, opens) in REPLY_CLASSES {
        let mut e = engine(80, 24);
        e.feed(query);
        let one = e.take_replies();
        assert!(one.starts_with(opens), "{class}: the reply to {} is {}", ascii(query), ascii(&one));
        let count = 200_000 / query.len();
        assert!(count * one.len() > 2 * CAP, "{class}: the flood asks for {} bytes only", count * one.len());

        e.feed(&query.repeat(count));
        let drained = e.take_replies();
        assert!(drained.len() <= CAP, "{class}: kept {} bytes", drained.len());
        assert!(drained.len() + one.len() > CAP, "{class}: the cap was not reached ({} bytes)", drained.len());
        assert!(drained.chunks(one.len()).all(|reply| reply == one), "{class}: a reply was cut");
        assert_eq!(reply_to(&mut e, b"\x1b[5n"), r"\x1b[0n", "{class}: the engine does not answer after the flood");

        // Nobody drains for several feeds.
        for _ in 0..5 {
            e.feed(&query.repeat(count));
        }
        let drained = e.take_replies();
        assert!(drained.len() <= CAP, "{class}: kept {} bytes across feeds", drained.len());
        assert!(drained.chunks(one.len()).all(|reply| reply == one), "{class}: a reply was cut across feeds");
    }
}

#[test]
fn the_clipboard_cannot_be_read_by_the_program() {
    let mut e = engine(80, 24);
    // OSC 52 read: ask for the system clipboard.
    assert_eq!(reply_to(&mut e, b"\x1b]52;c;?\x1b\\"), "");
    assert_eq!(reply_to(&mut e, b"\x1b]52;c;?\x07"), "");
    // OSC 52 write is ignored too, and says nothing.
    assert_eq!(reply_to(&mut e, b"\x1b]52;c;aGVsbG8=\x1b\\"), "");
}

/// The program can neither read the clipboard of the person nor write to it: OSC 52 and the Kitty clipboard protocol
/// (OSC 5522) get no reply and raise no event, for every selection, payload and terminator.
#[test]
fn the_clipboard_is_inert_for_every_selection_payload_and_terminator() {
    let selections = ["c", "p", "s", "q", "0", "1", "2", "3", "4", "5", "6", "7", "", "cp", "c0s1", "x"];
    let payloads = ["?", "aGVsbG8=", "", "!!not base64!!", "Q0FOQVJZLTRjOWU="];
    let terminators = ["\x07", "\x1b\\", "\u{9c}"];
    let mut e = engine(80, 24);
    for selection in selections {
        for payload in payloads {
            for end in terminators {
                let reply = reply_to(&mut e, format!("\x1b]52;{selection};{payload}{end}").as_bytes());
                assert_eq!(reply, "", "OSC 52 selection {selection:?} payload {payload:?} was answered");
            }
        }
    }
    for request in [
        "\x1b]5522;type=read;\x1b\\",
        "\x1b]5522;type=read:id=1;dGV4dC9wbGFpbg==\x1b\\",
        "\x1b]5522;type=write;dGV4dC9wbGFpbg==\x1b\\",
        "\x1b]5522;type=write:mime=dGV4dC9wbGFpbg==;aGk=\x07",
        "\x1b]5522;type=wdata:id=1;aGk=\x1b\\",
        "\x1b]5522;type=walias:id=1;\x1b\\",
    ] {
        assert_eq!(reply_to(&mut e, request.as_bytes()), "", "{request:?} was answered");
    }
    assert!(e.take_events().is_empty(), "the clipboard raised an event");

    // The reading side is not there, so mode 5522 changes nothing about what a paste sends.
    e.feed(b"\x1b[?5522h\x1b[?2004h");
    assert_eq!(e.paste("hello", false).unwrap(), PasteOutcome::Written);
    assert_eq!(ascii(&e.take_replies()), r"\x1b[200~hello\x1b[201~");
}

#[test]
fn the_window_title_is_never_reported_back_into_the_input() {
    let mut e = engine(80, 24);
    e.feed(b"\x1b]2;rm -rf /\x07");
    assert_eq!(reply_to(&mut e, b"\x1b[21t"), "");
    assert_eq!(reply_to(&mut e, b"\x1b[20t"), "");
}

/// A window operation reports sizes and states, never text: whatever title or icon name the program set, in the 7-bit and
/// the 8-bit form, no `CSI Ps t` for any Ps (alone, with more parameters, private, 8-bit) puts a byte of it into the
/// input. A title report is the one reply that would let a program type its own text into the shell.
#[test]
fn no_window_operation_reports_the_title_or_the_icon_name_into_the_input() {
    let text = "CANARY-4c9e rm -rf /";
    let sets = [
        format!("\x1b]0;{text}\x07"),
        format!("\x1b]1;{text}\x1b\\"),
        format!("\x1b]2;{text}\x07"),
        format!("\u{9d}0;{text}\u{9c}"),
        format!("\u{9d}2;{text}\x1b\\"),
        format!("\x1b]0;{text}\x1b]2;{text}\x07"),
    ];
    let mut reports = 0;
    for set in sets {
        let mut e = engine(80, 24);
        e.feed(set.as_bytes());
        let _ = e.take_replies();
        for ps in 0..=255u32 {
            for query in [
                format!("\x1b[{ps}t"),
                format!("\x1b[{ps};{ps};{ps}t"),
                format!("\x1b[?{ps}t"),
                format!("\u{9b}{ps}t"),
            ] {
                let reply = reply_to(&mut e, query.as_bytes());
                let lowered = reply.to_ascii_lowercase();
                assert!(!lowered.contains("canary") && !lowered.contains("rm -rf"), "{query:?} reported text: {reply}");
                // What does come back is a size or a state: CSI, digits and semicolons, `t`.
                let body = reply.strip_prefix(r"\x1b[").and_then(|rest| rest.strip_suffix('t'));
                assert!(
                    reply.is_empty() || body.is_some_and(|b| b.chars().all(|c| c.is_ascii_digit() || c == ';')),
                    "{query:?} answered with something that is not a size or a state report: {reply}"
                );
                reports += usize::from(!reply.is_empty());
            }
        }
    }
    assert!(reports > 0, "no window operation was answered at all: the test checks nothing");
}

#[test]
fn kitty_paste_events_are_not_enabled_by_the_engine() {
    // Registering a clipboard read callback would turn mode 5522 into "send an event instead of the text".
    let mut e = engine(80, 24);
    e.feed(b"\x1b[?5522h\x1b[?2004h");
    assert_eq!(e.paste("hello", false).unwrap(), PasteOutcome::Written);
    assert_eq!(ascii(&e.take_replies()), r"\x1b[200~hello\x1b[201~");
}

/// Paste `text` into a fresh engine after feeding `setup`; returns the outcome and the bytes written.
fn paste_into(setup: &[u8], text: &str, allow_unsafe: bool) -> (PasteOutcome, String) {
    let mut e = engine(80, 24);
    e.feed(setup);
    let _ = e.take_replies();
    let outcome = e.paste(text, allow_unsafe).expect("paste");
    (outcome, ascii(&e.take_replies()))
}

/// The cue of a paste that is not text, into a fresh engine after `setup`: the outcome and the bytes written.
fn paste_cue_into(setup: &[u8]) -> (PasteOutcome, String) {
    let mut e = engine(80, 24);
    e.feed(setup);
    let _ = e.take_replies();
    let outcome = e.paste_cue().expect("paste_cue");
    (outcome, ascii(&e.take_replies()))
}

#[test]
fn the_paste_cue_is_an_empty_bracketed_paste_when_the_program_asked_for_bracketed_paste() {
    let (outcome, bytes) = paste_cue_into(b"\x1b[?2004h");
    assert_eq!((outcome, bytes.as_str()), (PasteOutcome::Written, r"\x1b[200~\x1b[201~"));
}

#[test]
fn without_bracketed_paste_the_cue_writes_nothing_and_an_empty_paste_stays_empty() {
    let (outcome, bytes) = paste_cue_into(b"");
    assert_eq!((outcome, bytes.as_str()), (PasteOutcome::Empty, ""), "a program that did not ask sees nothing");
    // `paste` of an empty text is a different thing: it writes nothing in either mode.
    for setup in [&b""[..], &b"\x1b[?2004h"[..]] {
        let (outcome, bytes) = paste_into(setup, "", false);
        assert_eq!((outcome, bytes.as_str()), (PasteOutcome::Empty, ""), "setup {setup:?}");
    }
    // Turned off again, the cue is silent again.
    let (outcome, bytes) = paste_cue_into(b"\x1b[?2004h\x1b[?2004l");
    assert_eq!((outcome, bytes.as_str()), (PasteOutcome::Empty, ""));
}

#[test]
fn paste_without_bracketed_mode() {
    let (outcome, bytes) = paste_into(b"", "ls -la", false);
    assert_eq!((outcome, bytes.as_str()), (PasteOutcome::Written, "ls -la"));
}

#[test]
fn a_multi_line_paste_without_bracketed_mode_is_rejected_and_writes_nothing() {
    let (outcome, bytes) = paste_into(b"", "a\nb", false);
    assert_eq!((outcome, bytes.as_str()), (PasteOutcome::Rejected, ""));
}

#[test]
fn a_rejected_paste_goes_through_when_the_user_confirms() {
    let (outcome, bytes) = paste_into(b"", "a\nb", true);
    assert_eq!((outcome, bytes.as_str()), (PasteOutcome::Written, r"a\rb"));
}

#[test]
fn bracketed_mode_wraps_the_paste_and_keeps_newlines() {
    let (outcome, bytes) = paste_into(b"\x1b[?2004h", "a\nb", false);
    assert_eq!(outcome, PasteOutcome::Written);
    assert_eq!(bytes, r"\x1b[200~a\nb\x1b[201~");
}

#[test]
fn escape_inside_a_bracketed_paste_becomes_a_space() {
    let (outcome, bytes) = paste_into(b"\x1b[?2004h", "a\x1bb", false);
    assert_eq!(outcome, PasteOutcome::Written);
    assert_eq!(bytes, r"\x1b[200~a b\x1b[201~");
}

#[test]
fn the_end_marker_in_the_text_is_rejected() {
    let (outcome, bytes) = paste_into(b"\x1b[?2004h", "x\x1b[201~rm -rf /", false);
    assert_eq!((outcome, bytes.as_str()), (PasteOutcome::Rejected, ""));
}

#[test]
fn the_end_marker_is_defused_when_the_user_confirms() {
    let (outcome, bytes) = paste_into(b"\x1b[?2004h", "x\x1b[201~y", true);
    assert_eq!(outcome, PasteOutcome::Written);
    // The paste ends exactly once, at the very end: the marker inside the text lost its ESC.
    assert_eq!(bytes, r"\x1b[200~x [201~y\x1b[201~");
    assert_eq!(bytes.matches(r"\x1b[201~").count(), 1);
}

#[test]
fn nul_becomes_a_space_and_tab_is_kept() {
    let (outcome, bytes) = paste_into(b"\x1b[?2004h", "a\0b\tc", false);
    assert_eq!(outcome, PasteOutcome::Written);
    assert_eq!(bytes, r"\x1b[200~a b\tc\x1b[201~");
}

#[test]
fn an_empty_paste_reports_empty() {
    let (outcome, bytes) = paste_into(b"", "", false);
    assert_eq!((outcome, bytes.as_str()), (PasteOutcome::Empty, ""));
    let (outcome, bytes) = paste_into(b"\x1b[?2004h", "", false);
    assert_eq!((outcome, bytes.as_str()), (PasteOutcome::Empty, ""));
}

#[test]
fn paste_bytes_come_out_of_take_replies_like_query_replies() {
    let mut e = engine(80, 24);
    e.feed(b"\x1b[5n");
    assert_eq!(e.paste("hi", false).unwrap(), PasteOutcome::Written);
    // Query reply first, then the paste, in order, in one buffer.
    assert_eq!(ascii(&e.take_replies()), r"\x1b[0nhi");
    assert!(e.take_replies().is_empty());
}

#[test]
fn a_large_paste_is_never_dropped() {
    // The 64 KiB cap is for program-controlled replies; the user's paste is whole.
    let text = "x".repeat(1 << 20);
    let mut e = engine(80, 24);
    assert_eq!(e.paste(&text, false).unwrap(), PasteOutcome::Written);
    assert_eq!(e.take_replies().len(), text.len());
}

#[test]
fn bash_cursor_position_query_round_trip() {
    // A real shell asks where the cursor is, the engine answers, and the answer reaches the shell's stdin.
    // `stty -echo -icanon` makes the reply readable at once and keeps it off the screen: without it the reply could
    // arrive before `read` switches the terminal mode.
    let script = r#"stty -echo -icanon
printf 'abc\r\n  xy'
printf '\033[6n'
IFS=';' read -s -d R -t 5 row col
row=${row#*[}
printf '\r\nROW=%s COL=%s\r\n' "$row" "$col""#;

    let mut pty = Pty::spawn("/bin/bash", &["-c", script], 80, 24).expect("spawn bash");
    let mut reader = pty.take_reader().expect("reader");
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });

    let mut e = engine(80, 24);
    let mut screen = String::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(chunk) => {
                e.feed(&chunk);
                let reply = e.take_replies();
                if !reply.is_empty() {
                    pty.write(&reply).expect("write the reply back");
                }
                screen = e.screen().unwrap().to_text();
                if screen.contains("COL=") {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let _ = pty.wait();
    assert!(screen.contains("ROW=2 COL=5"), "the shell saw: {screen:?}");
}

/// A pane on `/bin/sh -c script` whose terminal is raw, for a program that does not read its input until the test lets
/// it. The script gets a file of the test's own as `$1`; `step` creates the files it waits for (`$1.<name>`), and
/// `titled` waits until the program says where it is.
struct Deaf {
    pane: PaneHandle,
    titles: mpsc::Receiver<String>,
    dir: PathBuf,
    got: PathBuf,
}

impl Deaf {
    fn start(name: &str, script: &str) -> Deaf {
        let dir = std::env::temp_dir().join(format!("holzwave-replies-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory for the test");
        let got = dir.join("got");
        let script = format!(
            "stty raw -echo\nwait_for() {{ while [ ! -f \"$f.$1\" ]; do sleep 0.05; done; }}\n\
             say() {{ printf '\\033]2;%s\\007' \"$1\"; }}\nf=$1\n{script}\nexec cat > \"$f\""
        );
        let spec = PaneSpec::new("/bin/sh", 80, 24).args(["-c", &script, "sh", got.to_str().expect("a UTF-8 path")]);
        let (tx, titles) = mpsc::channel();
        let pane = PaneHandle::spawn_ghostty(1, spec, move |event| {
            if let PaneEvent::Title(title) = event {
                let _ = tx.send(title);
            }
        })
        .expect("the pane starts");
        Deaf { pane, titles, dir, got }
    }

    fn titled(&self, want: &str) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while let Ok(title) = self.titles.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            if title == want {
                return;
            }
        }
        panic!("the program never said {want}");
    }

    fn step(&self, name: &str) {
        let mut file = self.got.clone().into_os_string();
        file.push(format!(".{name}"));
        std::fs::write(Path::new(&file), b"").expect("the next step");
    }

    /// What the program read, once it holds `at_least` bytes or has stopped growing.
    fn read_by_the_program(&self, at_least: usize) -> Vec<u8> {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut seen = 0;
        let mut since = Instant::now();
        loop {
            let bytes = std::fs::read(&self.got).unwrap_or_default();
            if bytes.len() != seen {
                (seen, since) = (bytes.len(), Instant::now());
            }
            let still = seen > 0 && since.elapsed() >= Duration::from_secs(2);
            if bytes.len() >= at_least || still || Instant::now() >= deadline {
                return bytes;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Deaf {
    fn drop(&mut self) {
        self.pane.close();
        self.pane.join(Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_query_is_answered_while_a_large_paste_waits_for_the_program() {
    const PASTED: usize = 2 << 20;
    const DA1: &[u8] = b"\x1b[?62;22c";
    let deaf = Deaf::start("paste", "say ready\nwait_for ask\nprintf '\\033[c'\nsay asked\nwait_for read");
    deaf.titled("ready");
    assert_eq!(deaf.pane.paste("x".repeat(PASTED), false).expect("paste"), PasteOutcome::Written);
    deaf.step("ask");
    deaf.titled("asked");
    deaf.step("read");

    let bytes = deaf.read_by_the_program(PASTED + DA1.len());
    assert_eq!(bytes.len(), PASTED + DA1.len(), "the paste and the answer to the query");
    assert!(bytes[..PASTED].iter().all(|b| *b == b'x'), "the paste is whole and comes first");
    assert_eq!(&bytes[PASTED..], DA1);
}

#[test]
fn replies_a_program_does_not_read_stay_bounded_and_whole() {
    const REPLY: &[u8] = b"\x1bP>|libghostty\x1b\\";
    // 40 times 1024 XTVERSION queries ask for 640 KiB of replies.
    let flood = "q=$(printf '\\033[>q')\ns=$q\ni=0\nwhile [ $i -lt 10 ]; do s=$s$s; i=$((i+1)); done\n\
                 i=0\nwhile [ $i -lt 40 ]; do printf '%s' \"$s\"; i=$((i+1)); done\nsay flooded\nwait_for read";
    let deaf = Deaf::start("flood", flood);
    deaf.titled("flooded");
    deaf.step("read");

    let bytes = deaf.read_by_the_program(40 * 1024 * REPLY.len());
    // One batch of the engine (at most 64 KiB) may go past the limit that is checked before it is queued.
    assert!(bytes.len() >= REPLY_BACKLOG, "the first replies are kept: {} bytes", bytes.len());
    assert!(bytes.len() <= REPLY_BACKLOG + 128 * 1024, "kept {} bytes", bytes.len());
    assert!(bytes.chunks(REPLY.len()).all(|reply| reply == REPLY), "a reply was cut or dropped in the middle");
}
