#![cfg(feature = "ghostty")]
// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

use holzwave_core::{GhosttyEngine, TerminalEngine};

fn engine(cols: u16, rows: u16) -> GhosttyEngine {
    GhosttyEngine::new(cols, rows, 1000).expect("engine")
}

#[test]
fn plain_text_lands_on_the_grid() {
    let mut e = engine(20, 4);
    e.feed(b"hello\r\nworld");
    let text = e.screen().unwrap().to_text();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "hello");
    assert_eq!(lines[1], "world");
}

#[test]
fn style_and_colour_are_resolved() {
    let mut e = engine(20, 2);
    e.feed(b"\x1b[1;38;2;255;128;0mX\x1b[0mY");
    let s = e.screen().unwrap();
    let (x, y) = (&s.cells[0], &s.cells[1]);
    assert_eq!(x.text, "X");
    assert!(x.bold);
    assert_eq!((x.fg.r, x.fg.g, x.fg.b), (255, 128, 0));
    assert!(!y.bold);
}

#[test]
fn unicode_and_wide_characters() {
    let mut e = engine(20, 2);
    e.feed("äöü 日本 🙂".as_bytes());
    let text = e.screen().unwrap().to_text();
    assert!(text.starts_with("äöü 日本 🙂"), "got {text:?}");
}

#[test]
fn cursor_follows_output() {
    let mut e = engine(20, 4);
    e.feed(b"abc\r\nde");
    let c = e.screen().unwrap().cursor.expect("cursor");
    assert_eq!((c.x, c.y), (2, 1));
}

#[test]
fn resize_changes_the_grid() {
    let mut e = engine(20, 4);
    e.resize(40, 10, (0, 0)).unwrap();
    assert_eq!(e.size().unwrap(), (40, 10));
    let s = e.screen().unwrap();
    assert_eq!((s.cols, s.rows), (40, 10));
    assert_eq!(s.cells.len(), 400);
}

#[test]
fn scrollback_can_be_scrolled_and_returns_to_bottom() {
    let mut e = engine(20, 5);
    for i in 0..100 {
        e.feed(format!("line {i}\r\n").as_bytes());
    }
    let live = e.screen().unwrap();
    assert!(live.scrollbar.at_bottom());
    assert!(live.scrollbar.total > 100);

    e.scroll(-10);
    let up = e.screen().unwrap();
    assert!(!up.scrollbar.at_bottom());
    assert_eq!(up.scrollbar.offset + 10, live.scrollbar.offset);
    assert_ne!(up.to_text(), live.to_text());

    e.scroll_to_bottom();
    assert_eq!(e.screen().unwrap().to_text(), live.to_text());
}

#[test]
fn one_cell_holds_a_bounded_cluster_however_many_marks_a_program_writes() {
    // The bound is the engine library's; a frame and a screen carry every code point a cell holds.
    let mut e = GhosttyEngine::new(20, 5, 100).expect("engine");
    e.feed(b"a");
    for _ in 0..100 {
        e.feed("\u{301}".repeat(1000).as_bytes());
    }
    let screen = e.screen().expect("screen");
    let cluster = &screen.cells[0].text;
    assert!(cluster.starts_with("a\u{301}"), "{cluster:?}");
    assert!(cluster.chars().count() <= 65, "{} code points in one cell", cluster.chars().count());
}
