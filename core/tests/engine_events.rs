// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! What a program tells the terminal and the shell shows: the window title (OSC 0 and 2), the working directory
//! (OSC 7) and the bell (BEL). Both are program-controlled text, so they arrive length-capped and free of control characters, and OSC 7 is only ever turned into an absolute path without `..`.
#![cfg(feature = "ghostty")]

mod common;

use std::path::PathBuf;

use common::{ascii, engine};
use holzwave_core::TerminalEngine;
use holzwave_core::engine::{EngineEvent, MAX_EVENT_BYTES, parse_osc7, sanitize_program_bytes, sanitize_program_path, sanitize_program_text};

fn title(s: &str) -> EngineEvent {
    EngineEvent::Title(s.to_owned())
}

#[test]
fn osc_2_is_a_title_event_and_events_are_taken_once() {
    let mut e = engine(20, 3);
    e.feed(b"\x1b]2;hello\x07");
    assert_eq!(e.take_events(), vec![title("hello")]);
    assert!(e.take_events().is_empty(), "an event is delivered once");
}

#[test]
fn osc_0_and_st_terminated_titles_are_events_too() {
    let mut e = engine(20, 3);
    e.feed(b"\x1b]0;first\x1b\\\x1b]2;second\x07");
    assert_eq!(e.take_events(), vec![title("first"), title("second")]);
}

#[test]
fn an_oversized_title_is_cut_to_4096_bytes_on_a_character_boundary() {
    let mut e = engine(20, 3);
    e.feed(format!("\x1b]2;{}\x07", "a".repeat(10_000)).as_bytes());
    // Whatever libghostty itself keeps of a 10 000 character title, no more than the cap gets through.
    for ev in e.take_events() {
        let EngineEvent::Title(t) = ev else { panic!("unexpected event {ev:?}") };
        assert!(t.len() <= MAX_EVENT_BYTES, "{} bytes", t.len());
    }

    // Three-byte characters: 4096 is not a multiple of three, so the cut must step back to a boundary.
    let cut = sanitize_program_text(&"\u{65E5}".repeat(4000));
    assert_eq!(cut, "\u{65E5}".repeat(1365));
    assert_eq!(cut.len(), 4095);
    let ascii_cut = sanitize_program_text(&"a".repeat(10_000));
    assert_eq!(ascii_cut.len(), MAX_EVENT_BYTES);
}

#[test]
fn program_bytes_that_are_not_utf8_are_replaced_and_bounded() {
    // libghostty-vt hands the title and the working directory over as bytes: they need not be UTF-8.
    assert_eq!(sanitize_program_bytes(b"ok \xff\xfe done"), "ok \u{FFFD}\u{FFFD} done");
    assert_eq!(sanitize_program_bytes(b"a\x1bb\x00c"), "abc");
    assert_eq!(sanitize_program_bytes(b""), "");
    assert_eq!(sanitize_program_bytes("\u{65E5}".as_bytes()), "\u{65E5}");

    // Huge input is cut before it is converted, and the result keeps the cap.
    let huge = vec![0xffu8; 1_000_000];
    let cut = sanitize_program_bytes(&huge);
    assert!(cut.len() <= MAX_EVENT_BYTES, "{} bytes", cut.len());
    assert!(!cut.is_empty());
}

#[test]
fn control_characters_are_removed_from_text_a_program_controls() {
    assert_eq!(sanitize_program_text("a\u{1}b\u{1b}c\u{7f}d\u{85}e\u{9b}f\u{9f}g\tz\nq"), "abcdefgzq");
    assert_eq!(sanitize_program_text("plain \u{65E5}\u{1F600} text"), "plain \u{65E5}\u{1F600} text");
    assert_eq!(sanitize_program_text(""), "");

    // The same through the engine: whatever the terminal lets through carries no control character.
    let mut e = engine(20, 3);
    e.feed("\x1b]2;a\u{85}b\u{7f}c\u{9b}d\x07".as_bytes());
    for ev in e.take_events() {
        let EngineEvent::Title(t) = ev else { panic!("unexpected event {ev:?}") };
        assert!(!t.chars().any(char::is_control), "title {t:?}");
    }
}

#[test]
fn osc_7_is_a_pwd_event_with_the_raw_string() {
    let mut e = engine(20, 3);
    e.feed(b"\x1b]7;file://localhost/Users/me/src%20dir\x07");
    assert_eq!(e.take_events(), vec![EngineEvent::Pwd("file://localhost/Users/me/src%20dir".to_owned())]);
}

#[test]
fn parse_osc7_returns_the_host_and_the_decoded_absolute_path() {
    assert_eq!(
        parse_osc7("file://localhost/Users/me/src%20dir"),
        Some(("localhost".to_owned(), PathBuf::from("/Users/me/src dir")))
    );
    assert_eq!(parse_osc7("file:///tmp"), Some((String::new(), PathBuf::from("/tmp"))));
    assert_eq!(parse_osc7("file://box/"), Some(("box".to_owned(), PathBuf::from("/"))));
    // UTF-8 and upper-case hex digits.
    assert_eq!(
        parse_osc7("file://box/home/j%C3%BCrgen/%7Ex"),
        Some(("box".to_owned(), PathBuf::from("/home/j\u{fc}rgen/~x")))
    );
    // A dot inside a name is a name.
    assert_eq!(parse_osc7("file://box/a..b/.hidden"), Some(("box".to_owned(), PathBuf::from("/a..b/.hidden"))));
}

#[test]
fn parse_osc7_refuses_what_could_point_anywhere() {
    for bad in [
        "",
        "relative/path",
        "file:relative",
        "file://host",
        "file://host/a/../b",
        "file://host/..",
        "file://host/%2e%2e/etc",
        "file://host/a%2F..%2Fb",
        "http://host/a",
        "ftp://host/a",
        "FILE//host/a",
        "file://host/a%00b",
        "file://host/a%1bb",
        "file://host/a%zzb",
        "file://host/a%",
        "file://host/a%c3",
        "file://ho\x07st/a",
        "file://host/a\x01b",
    ] {
        assert_eq!(parse_osc7(bad), None, "{bad:?}");
    }
    let long = format!("file://host/{}", "a".repeat(MAX_EVENT_BYTES));
    assert_eq!(parse_osc7(&long), None, "longer than the cap");
    assert_eq!(parse_osc7(&"%".repeat(1 << 20)), None);
}

#[test]
fn a_lone_bell_is_one_bell_event() {
    let mut e = engine(20, 3);
    e.feed(b"\x07");
    assert_eq!(e.take_events(), vec![EngineEvent::Bell]);
    assert!(e.take_events().is_empty(), "an event is delivered once");
}

#[test]
fn a_run_of_bells_in_one_feed_is_folded_into_one_event() {
    let mut e = engine(20, 3);
    e.feed(b"\x07\x07\x07");
    assert_eq!(e.take_events(), vec![EngineEvent::Bell]);
}

#[test]
fn the_bell_that_ends_a_title_is_a_terminator_and_makes_only_the_title_event() {
    let mut e = engine(20, 3);
    e.feed(b"\x1b]2;done\x07");
    assert_eq!(e.take_events(), vec![title("done")]);
    // ST-terminated, then a real bell after it.
    e.feed(b"\x1b]2;again\x1b\\\x07");
    assert_eq!(e.take_events(), vec![title("again"), EngineEvent::Bell]);
}

#[test]
fn clipboard_escapes_make_no_event_and_no_reply() {
    let mut e = engine(20, 3);
    e.take_replies();
    // OSC 52 write and read, ended by BEL: no clipboard callbacks, and a terminator is no bell.
    e.feed(b"\x1b]52;c;aGVsbG8=\x07\x1b]52;c;?\x07");
    assert!(e.take_events().is_empty());
    assert_eq!(ascii(&e.take_replies()), "");
}

#[test]
fn a_d_mark_fed_to_the_engine_is_a_command_end_event_with_its_status() {
    let mut e = engine(20, 3);
    e.feed(b"\x1b]133;D;3\x1b\\");
    assert_eq!(e.take_events(), vec![EngineEvent::CommandEnd { exit: Some(3) }]);
    assert!(e.take_events().is_empty(), "an event is delivered once");

    e.feed(b"\x1b]133;D\x07");
    assert_eq!(e.take_events(), vec![EngineEvent::CommandEnd { exit: None }]);

    // The other marks of the protocol make no event; a bell after the mark is a bell.
    e.feed(b"\x1b]133;A\x07\x1b]133;B\x07\x1b]133;C\x07");
    assert!(e.take_events().is_empty());
}

#[test]
fn two_identical_marks_in_a_row_fold_into_one_event() {
    let mut e = engine(20, 3);
    e.feed(b"\x1b]133;D;1\x07\x1b]133;D;1\x1b\\");
    assert_eq!(e.take_events(), vec![EngineEvent::CommandEnd { exit: Some(1) }]);
    e.feed(b"\x1b]133;D;1\x07\x1b]133;D;0\x07");
    assert_eq!(
        e.take_events(),
        vec![EngineEvent::CommandEnd { exit: Some(1) }, EngineEvent::CommandEnd { exit: Some(0) }]
    );
}

#[test]
fn the_terminator_of_a_d_mark_is_no_bell() {
    let mut e = engine(20, 3);
    e.feed(b"\x1b]133;D;0\x07");
    assert_eq!(e.take_events(), vec![EngineEvent::CommandEnd { exit: Some(0) }]);
}

/// A program can change its title as fast as it can write, and nobody reads the queue while it does: the queue holds at
/// most 64 events, drops the oldest and keeps the newest, so what the page shows next is the latest title.
#[test]
fn a_flood_of_titles_keeps_the_newest_64_events() {
    let mut e = engine(20, 3);
    for n in 0..10_000 {
        e.feed(format!("\x1b]2;title {n}\x07").as_bytes());
    }
    let events = e.take_events();
    assert!(events.len() <= 64, "{} events are waiting", events.len());
    assert_eq!(events.len(), 64, "the queue keeps all 64 places, not fewer");
    assert_eq!(events.first(), Some(&title("title 9936")), "the oldest event kept is the 64th from the end");
    assert_eq!(events.last(), Some(&title("title 9999")), "the newest title is the last event");
    assert!(e.take_events().is_empty(), "an event is delivered once");

    // The same through the other program-controlled events, mixed: still at most 64 at a time.
    for n in 0..5_000 {
        e.feed(format!("\x1b]2;again {n}\x07\x1b]7;file:///tmp/{n}\x07\x07").as_bytes());
    }
    assert!(e.take_events().len() <= 64);
}

#[test]
fn a_title_loses_what_reorders_it_and_keeps_an_emoji_family() {
    let mut e = engine(20, 3);
    e.feed("\x1b]2;report\u{202E}fdp \u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\x07".as_bytes());
    assert_eq!(e.take_events(), vec![title("reportfdp \u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}")]);
}

#[test]
fn a_working_directory_is_a_path_and_arrives_as_it_was_sent() {
    let mut e = engine(40, 3);
    let pwd = "file://localhost/Users/me/a\u{200D}b\u{200B}\u{202E}c";
    e.feed(format!("\x1b]7;{pwd}\x07").as_bytes());
    assert_eq!(e.take_events(), vec![EngineEvent::Pwd(pwd.to_owned())]);
    // Control characters still go.
    assert_eq!(sanitize_program_path(b"/a\x1bb\x00c"), "/abc");
}
