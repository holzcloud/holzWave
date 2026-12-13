// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
#![cfg(feature = "ghostty")]

//! The traps of the upgrade to libghostty-vt 1.1.0 and its new binding: places where a default changed or was never
//! what the engine needs, so that code which leaves the value out still compiles and behaves differently. Each test
//! guards one of them.
//!
//! Every test here goes through `GhosttyEngine` only, so what is tested is what the engine itself sets, the
//! process-wide PNG decoder included (see `png_hook_order.rs`).

mod kitty_support;

use holzwave_core::engine::{CursorStyle, EngineEvent, SelectOp};
use holzwave_core::{GhosttyEngine, TerminalEngine};
use kitty_support::{apc, png_rgba, seeded_pixels};

/// The bound of the snapshots taken here, far above what they need.
const SNAPSHOT: usize = 1024 * 1024;

/// Trap: the scrollback byte default. The library keeps about 10 000 bytes of history unless the engine removes that
/// limit, and passing no value restores the default, so a limit counted in lines alone silently keeps a few hundred
/// rows.
///
/// The library prunes whole pages of history, so what is kept for a limit is up to one page below it (`scrollback.rs`
/// measures the page). [`PAGE_MARGIN`] is more than a page holds at this width.
#[test]
fn a_limit_of_five_thousand_long_lines_keeps_that_history_and_not_ten_thousand_bytes_of_it() {
    const LIMIT: u64 = 5000;
    const COLS: u16 = 200;
    const PAGE_MARGIN: u64 = 500;
    let mut engine = GhosttyEngine::new(COLS, 24, LIMIT as usize).expect("engine");
    let line = "x".repeat(usize::from(COLS));
    for _ in 0..6000 {
        engine.feed(line.as_bytes());
        engine.feed(b"\r\n");
    }
    let total = engine.screen().expect("screen").scrollbar.total;
    assert!(total >= LIMIT - PAGE_MARGIN, "only {total} rows of {COLS} characters are kept for a limit of {LIMIT} lines");
    assert!(total < 6000, "{total} rows kept: the line limit no longer prunes");
}

/// Trap: the formatter defaults. A new formatter does not join soft wraps, so a copy that leaves the option out breaks
/// one long line into several.
#[test]
fn a_copied_line_holds_only_its_visible_characters_and_a_wrapped_line_stays_one_line() {
    let mut engine = GhosttyEngine::new(20, 6, 100).expect("engine");
    engine.feed(b"\x1b[1;31mbold red\x1b[0m \x1b]8;;https://example.com/\x1b\\link\x1b]8;;\x1b\\   \r\n");
    engine.feed(b"\x1b[32mthis line is longer than twenty columns\x1b[0m   \r\n");
    engine.select(SelectOp::All).expect("select all");
    let copied = engine.selection_text().expect("copy").expect("something is selected");
    assert_eq!(copied, "bold red link\nthis line is longer than twenty columns");
}

/// Trap: the formatter defaults. A formatter without a selection writes the whole screen, so a copy that does not ask
/// for the selection first puts everything on the clipboard when nothing is selected.
#[test]
fn a_copy_with_nothing_selected_gives_no_text() {
    let mut engine = GhosttyEngine::new(20, 6, 100).expect("engine");
    engine.feed(b"text on the screen\r\n");
    assert_eq!(engine.selection_text().expect("copy"), None);
}

/// Trap: the formatter defaults. A new formatter carries the palette and leaves out the modes, the scrolling region,
/// the tab stops and the working directory, so a snapshot that leaves the options out rebuilds another terminal.
#[test]
fn a_snapshot_holds_the_scrolling_region_the_tab_stops_the_working_directory_and_the_cursor_shape() {
    let mut source = GhosttyEngine::new(40, 12, 100).expect("engine");
    source.feed(b"\x1b]7;file://host/tmp/work\x1b\\");
    source.feed(b"\x1b[1;1Habove the region\x1b[3;1Hfirst in region\x1b[12;1Hbelow the region");
    // One tab stop, at column 13, and a scrolling region of rows 3 to 10.
    source.feed(b"\x1b[3g\x1b[1;13H\x1bH\x1b[3;10r");
    // A steady bar cursor, placed inside the region.
    source.feed(b"\x1b[6 q\x1b[5;4H");

    let snapshot = source.snapshot_vt(0, SNAPSHOT).expect("snapshot");
    assert!(
        !snapshot.windows(4).any(|w| w == b"\x1b]4;"),
        "the snapshot carries the palette, which belongs to the engine that draws"
    );
    let mut copy = GhosttyEngine::new(40, 12, 100).expect("engine");
    copy.feed(&snapshot);

    let cursor = copy.screen().expect("screen").cursor.expect("cursor");
    assert_eq!((cursor.x, cursor.y, cursor.style), (3, 4, CursorStyle::Bar), "the cursor and its shape");
    let events = copy.take_events();
    assert!(
        events.iter().any(|e| matches!(e, EngineEvent::Pwd(pwd) if pwd == "file://host/tmp/work")),
        "the working directory: {events:?}"
    );

    // A line feed on the last row of the region scrolls the region only.
    copy.feed(b"\x1b[10;1H\nlast in region");
    let text = copy.screen().expect("screen").to_text();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "above the region", "the scrolling region: {text:?}");
    assert_eq!(lines[9], "last in region", "the scrolling region: {text:?}");
    assert_eq!(lines[11], "below the region", "the scrolling region: {text:?}");
    assert!(!text.contains("first in region"), "the scrolling region did not scroll: {text:?}");

    // A tab from the first column goes to the one stop.
    copy.feed(b"\x1b[2;1H\t#");
    let text = copy.screen().expect("screen").to_text();
    assert_eq!(text.lines().nth(1), Some("            #"), "the tab stops");
}

/// Trap: the PNG decoder hook. It is process-wide, and a terminal without it answers every PNG with an error. The engine
/// installs its bounded decoder before its first terminal.
#[test]
fn a_png_sent_with_the_kitty_protocol_is_decoded_and_placed() {
    let mut engine = GhosttyEngine::new(40, 10, 100).expect("engine");
    engine.resize(40, 10, (8, 16)).expect("resize");
    let before = engine.update().expect("update").images.map_or(0, |list| list.len());
    assert!(engine.image_generation(7).is_none());

    let png = png_rgba(4, 4, &seeded_pixels(3, 16, 4));
    engine.feed(&apc("a=T,f=100,i=7,c=2,r=1", &png));

    let replies = engine.take_replies().escape_ascii().to_string();
    assert!(replies.contains("i=7;OK"), "the PNG was refused: {replies:?}");
    let images = engine.update().expect("update").images.expect("the placement list changed");
    assert_eq!(images.len(), before + 1, "one image more is placed");
    let generation = engine.image_generation(7).expect("stored");
    let chunk = engine.image_chunk(7, generation, 0, 64).expect("pixels");
    assert_eq!(chunk.total, 4 * 4 * 4, "decoded to RGBA pixels");
}
