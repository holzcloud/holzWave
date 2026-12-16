// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! What the terminal does today, pinned byte for byte, so that an engine upgrade can be judged case by case.
//!
//! The goldens in `core/tests/fixtures/engine_parity/` were written by the engine before the upgrade; a test with a
//! comment naming an upstream change holds what libghostty-vt 1.1.0 does instead. A mismatch is
//! either a regression to fix or an upstream change to record: read the difference first, and rewrite a golden
//! (`UPDATE_FIXTURES=1`) only once the change is a wanted one.
//!
//! The engine is driven through the [`TerminalEngine`] trait only, so this file compiles against every binding of the
//! terminal library. Inputs are short and fixed: no clock and no randomness.
#![cfg(feature = "ghostty")]

mod common;

use std::path::PathBuf;

use common::engine;
use holzwave_core::engine::{
    Mods, MouseAction, MouseButton, MouseEvent, SearchOp, SelectMode, SelectOp, WheelEvent, WheelOutcome,
};
use holzwave_core::pane::DEFAULT_SCROLLBACK;
use holzwave_core::textread::TextRegion;
use holzwave_core::{GhosttyEngine, TerminalEngine};

/// The bound of every snapshot taken here; far above what the small probe screens need.
const SNAPSHOT_BYTES: usize = 256 * 1024;

fn golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/engine_parity").join(format!("{name}.txt"))
}

/// Compare `bytes` with the golden `name`, stored as the escaped text of the byte string. `UPDATE_FIXTURES=1` writes
/// the golden instead.
fn golden(name: &str, bytes: &[u8]) {
    let text = format!("b\"{}\"\n", bytes.escape_ascii());
    let path = golden_path(name);
    if common::update_fixtures() {
        std::fs::create_dir_all(path.parent().expect("a golden has a folder")).expect("create the golden folder");
        std::fs::write(&path, &text).expect("write the golden");
        return;
    }
    let on_disk = std::fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!("{} cannot be read ({error}); run this test with UPDATE_FIXTURES=1 to write it", path.display())
    });
    assert_eq!(on_disk, text, "the golden is stale; run this test with UPDATE_FIXTURES=1 and review the change");
}

/// The bytes the engine writes back to the program for `query`, after it was fed `setup`.
fn reply_to(setup: &[u8], query: &[u8]) -> Vec<u8> {
    let mut e = engine(80, 24);
    e.feed(setup);
    e.take_replies();
    e.feed(query);
    e.take_replies()
}

/// The visible screen as text, the cursor cell and the number of rows above the screen.
fn state_of(e: &mut impl TerminalEngine) -> String {
    let screen = e.screen().expect("screen");
    let cursor = screen.cursor.map(|c| (c.x, c.y));
    format!("scrollback {} cursor {cursor:?}\n{}", e.scrollback_rows(), screen.to_text())
}

/// The first `count` cells of row `y`, each as its text and how many columns it takes.
fn cells_of(e: &mut impl TerminalEngine, y: u16, count: u16) -> String {
    let screen = e.screen().expect("screen");
    let row = usize::from(y) * usize::from(screen.cols);
    (0..usize::from(count))
        .map(|x| format!("{x}={:?}/{:?}", screen.cells[row + x].text, screen.cells[row + x].width))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The text a selection of `mode` started at the cell `(x, y)` copies, `None` when it holds no text.
fn copied(e: &mut impl TerminalEngine, x: u16, y: u16, mode: SelectMode) -> Option<String> {
    e.select(SelectOp::Begin { x, y, mode }).expect("select");
    e.selection_text().expect("selection_text")
}

#[test]
fn a_line_that_exactly_fills_the_width_copies_as_one_line() {
    // A line break right after the last column: the line stays a line of its own.
    let mut broken = engine(20, 5);
    broken.feed(b"abcdefghijklmnopqrst\r\nsecond line");
    let first = copied(&mut broken, 3, 0, SelectMode::Line);

    // No line break: the text goes on in the next row, and a copy joins the two rows without one.
    let mut wrapped = engine(20, 5);
    wrapped.feed(b"abcdefghijklmnopqrstuvwxy\r\nsecond line");
    let joined = copied(&mut wrapped, 3, 0, SelectMode::Line);

    let record = format!("broken: {first:?}\nwrapped: {joined:?}\n");
    golden("line_that_exactly_fills_the_width", record.as_bytes());
}

// ---- what leaves the terminal as bytes and text ----

/// A screen with a history above it: colours, bold, a hyperlink, wide characters, a scrolling region, a bar cursor.
fn probe_screen() -> GhosttyEngine {
    let mut e = engine(20, 6);
    for n in 1..=8 {
        e.feed(format!("history {n}\r\n").as_bytes());
    }
    e.feed(b"\x1b[31mred\x1b[0m \x1b[1mbold\x1b[0m \x1b[48;5;25mindexed\x1b[0m\r\n");
    e.feed(b"\x1b[38;2;1;2;3mtrue\x1b[0m \x1b]8;;https://example.org/a\x1b\\link\x1b]8;;\x1b\\\r\n");
    e.feed("wide \u{4e16}\u{754c} end".as_bytes());
    e.feed(b"\x1b[2;5r\x1b[5 q\x1b[4;3H");
    e
}

#[test]
fn a_snapshot_of_a_probe_screen_keeps_its_bytes() {
    let mut e = probe_screen();
    let snapshot = e.snapshot_vt(3, SNAPSHOT_BYTES).expect("snapshot");
    golden("snapshot_of_a_probe_screen", &snapshot);
}

#[test]
fn a_double_click_copies_one_word() {
    let mut e = engine(40, 3);
    e.feed(b"one two-three_four /usr/bin, \"five\"");
    let record = [5u16, 20, 30, 3].map(|x| format!("column {x}: {:?}", copied(&mut e, x, 0, SelectMode::Word)));
    golden("double_click_word", record.join("\n").as_bytes());
}

#[test]
fn a_wrapped_line_is_copied_without_a_line_break() {
    let mut e = engine(10, 5);
    e.feed(b"0123456789abcdefghij-end\r\nnext");
    let line = copied(&mut e, 2, 1, SelectMode::Line);
    e.select(SelectOp::Begin { x: 7, y: 0, mode: SelectMode::Cell }).expect("begin");
    e.select(SelectOp::Extend { x: 3, y: 3 }).expect("extend");
    let dragged = e.selection_text().expect("selection_text");
    golden("copy_of_a_wrapped_line", format!("line: {line:?}\ndragged: {dragged:?}").as_bytes());
}

#[test]
fn trailing_blanks_are_left_out_of_a_copied_line() {
    let mut e = engine(20, 5);
    e.feed(b"padded      \r\n\x1b[44mcoloured    \x1b[0m\r\n  indented\r\n\r\nlast");
    let lines = [0u16, 1, 2, 3].map(|y| format!("row {y}: {:?}", copied(&mut e, 0, y, SelectMode::Line)));
    e.select(SelectOp::All).expect("all");
    let all = e.selection_text().expect("selection_text");
    golden("copy_without_trailing_blanks", format!("{}\nall: {all:?}", lines.join("\n")).as_bytes());
}

#[test]
fn reading_the_visible_screen_gives_its_text() {
    let mut e = probe_screen();
    let read = e.read_text(TextRegion::Screen, 4096).expect("read_text").expect("text on the screen");
    let record = format!("hidden {:?} truncated {}\n{}", read.hidden, read.truncated, read.text);
    golden("read_text_of_the_screen", record.as_bytes());
}

#[test]
fn a_screen_gives_wide_and_combined_characters_these_widths() {
    let mut e = engine(30, 4);
    e.feed("a\u{4e16}b e\u{301}\r\n".as_bytes());
    e.feed("\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}x\r\n".as_bytes());
    e.feed("\u{1f1e8}\u{1f1ed}x \u{2764}\u{fe0f}x".as_bytes());
    let record = [cells_of(&mut e, 0, 7), cells_of(&mut e, 1, 4), cells_of(&mut e, 2, 8)].join("\n");
    golden("cell_widths", record.as_bytes());
}

// ---- history, the empty pane and search ----

#[test]
fn three_thousand_lines_stay_in_the_history_of_a_pane_with_the_default_limit() {
    let mut e = GhosttyEngine::new(80, 24, DEFAULT_SCROLLBACK).expect("engine");
    for n in 0..3000 {
        e.feed(format!("line {n:04}\r\n").as_bytes());
    }
    let record = format!("scrollback rows: {}", e.scrollback_rows());
    golden("scrollback_after_three_thousand_lines", record.as_bytes());
}

#[test]
fn an_empty_pane_has_no_history_no_selection_and_nothing_in_its_tail() {
    let mut e = engine(20, 5);
    let tail = e.snapshot_vt(100, SNAPSHOT_BYTES).expect("snapshot");
    let rows = e.scrollback_rows();
    let selection = e.selection_text().expect("selection_text");
    let read = e.read_text(TextRegion::Screen, 4096).expect("read_text").map(|read| read.text);
    let mut record = format!("scrollback {rows} selection {selection:?} text {read:?}\nsnapshot: ").into_bytes();
    record.extend_from_slice(&tail);
    golden("empty_pane", &record);
}

#[test]
fn an_empty_needle_finds_nothing() {
    let mut e = engine(20, 5);
    e.feed(b"hello\r\nhello");
    let state = e.search(SearchOp::Set(String::new())).expect("search");
    let update = e.update().expect("update");
    let record = format!("{state:?}\nsearch {:?} matches {:?}", update.search, update.matches);
    golden("empty_needle", record.as_bytes());
}

#[test]
fn stepping_through_matches_keeps_the_same_positions_across_a_resize() {
    let mut e = engine(20, 5);
    for n in 1..=100 {
        let needle = if n % 10 == 0 { " hello" } else { "" };
        let end = if n < 100 { "\r\n" } else { "" };
        e.feed(format!("line{n:03}{needle}{end}").as_bytes());
    }
    let mut record = Vec::new();
    let mut step = |e: &mut GhosttyEngine, name: &str, op: Option<SearchOp>| {
        let state = op.map(|op| e.search(op).expect("search"));
        let update = e.update().expect("update");
        let state = state.or(update.search).expect("a search is active");
        let place = state.current.map(|current| current + 1);
        let current: Vec<(u16, u16, u16)> =
            update.matches.iter().filter(|m| m.current).map(|m| (m.y, m.x0, m.x1)).collect();
        record.push(format!(
            "{name}: {place:?} of {} top {} current {current:?}",
            state.total, update.scrollbar.offset
        ));
    };
    step(&mut e, "set", Some(SearchOp::Set("hello".to_owned())));
    step(&mut e, "next", Some(SearchOp::Next));
    step(&mut e, "next", Some(SearchOp::Next));
    step(&mut e, "prev", Some(SearchOp::Prev));
    e.resize(30, 8, (0, 0)).expect("resize");
    step(&mut e, "resize", None);
    step(&mut e, "next", Some(SearchOp::Next));
    golden("search_order", record.join("\n").as_bytes());
}

// ---- what goes back to the program ----

#[test]
fn the_primary_device_attributes_reply_is_kept() {
    golden("reply_primary_device_attributes", &reply_to(b"", b"\x1b[c"));
}

#[test]
fn the_secondary_device_attributes_reply_is_kept() {
    golden("reply_secondary_device_attributes", &reply_to(b"", b"\x1b[>c"));
}

#[test]
fn the_terminal_name_and_version_reply_is_kept() {
    golden("reply_xtversion", &reply_to(b"", b"\x1b[>q"));
}

/// What a paste into a terminal fed `setup` does, without and with the user's consent to an unsafe text.
fn paste_record(setup: &[u8], text: &str) -> Vec<u8> {
    let mut record = Vec::new();
    for allow_unsafe in [false, true] {
        let mut e = engine(80, 24);
        e.feed(setup);
        let outcome = e.paste(text, allow_unsafe).expect("paste");
        record.extend_from_slice(format!("allow_unsafe {allow_unsafe}: {outcome:?} ").as_bytes());
        record.extend_from_slice(&e.take_replies());
        record.push(b'\n');
    }
    record
}

const PASTED: &str = "echo one\necho two\x1b[201~echo three\r\n";

#[test]
fn a_paste_of_several_lines_into_a_bracketed_paste_program_sends_these_bytes() {
    golden("paste_bracketed", &paste_record(b"\x1b[?2004h", PASTED));
}

#[test]
fn a_paste_of_several_lines_without_bracketed_paste_sends_these_bytes() {
    golden("paste_unbracketed", &paste_record(b"", PASTED));
}

/// An 80x24 terminal with 8x16 pixel cells whose program tracks the mouse in the SGR format.
fn sgr_mouse() -> GhosttyEngine {
    let mut e = engine(80, 24);
    e.resize(80, 24, (8, 16)).expect("resize");
    e.feed(b"\x1b[?1000h\x1b[?1006h");
    e
}

#[test]
fn a_wheel_step_in_sgr_mouse_mode_sends_these_bytes() {
    let mut e = sgr_mouse();
    let mut record = Vec::new();
    for rows in [-1, 1, -3] {
        let event = WheelEvent { rows, mods: Mods::NONE, x: 20.0, y: 40.0 };
        record.extend_from_slice(format!("rows {rows}: ").as_bytes());
        match e.wheel(&event).expect("wheel") {
            WheelOutcome::Bytes(bytes) => record.extend_from_slice(&bytes),
            other => record.extend_from_slice(format!("{other:?}").as_bytes()),
        }
        record.push(b'\n');
    }
    golden("mouse_wheel_sgr", &record);
}

#[test]
fn a_click_in_sgr_mouse_mode_sends_these_bytes() {
    let mut e = sgr_mouse();
    let mut record = Vec::new();
    for action in [MouseAction::Press, MouseAction::Release] {
        let event = MouseEvent { action, button: MouseButton::Left, mods: Mods::NONE, x: 20.0, y: 40.0 };
        record.extend_from_slice(&e.mouse(&event).expect("mouse"));
    }
    golden("mouse_click_sgr", &record);
}

// ---- cases that the upstream release notes and a probe of the new engine name as changed ----

// libghostty-vt 1.1.0: XTQMODKEYS is answered with the modifyOtherKeys state instead of being ignored.
#[test]
fn a_modifier_keys_query_gets_this_reply() {
    let mut record = reply_to(b"", b"\x1b[?4m");
    record.push(b'|');
    record.extend_from_slice(&reply_to(b"\x1b[>4;2m", b"\x1b[?4m"));
    golden("reply_modifier_keys_query", &record);
}

// libghostty-vt 1.1.0: mode 9001 (win32-input-mode) is tracked, so DECRQM reports it as known instead of unknown.
#[test]
fn a_query_for_the_win32_input_mode_gets_this_reply() {
    golden("reply_win32_input_mode_query", &reply_to(b"", b"\x1b[?9001$p"));
}

// libghostty-vt 1.1.0: the printer status report is answered (no printer) instead of being ignored.
#[test]
fn a_printer_status_query_gets_this_reply() {
    golden("reply_printer_status", &reply_to(b"", b"\x1b[?15n"));
}

// libghostty-vt 1.1.0: the user-defined keys report is answered (locked) instead of being ignored.
#[test]
fn a_user_defined_keys_query_gets_this_reply() {
    golden("reply_user_defined_keys", &reply_to(b"", b"\x1b[?25n"));
}

// libghostty-vt 1.1.0: the keyboard status report is answered instead of being ignored.
#[test]
fn a_keyboard_status_query_gets_this_reply() {
    golden("reply_keyboard_status", &reply_to(b"", b"\x1b[?26n"));
}

// libghostty-vt 1.1.0: both locator reports are answered (no locator, unknown type) instead of being ignored.
#[test]
fn a_locator_status_query_gets_this_reply() {
    let mut record = reply_to(b"", b"\x1b[?55n");
    record.push(b'|');
    record.extend_from_slice(&reply_to(b"", b"\x1b[?56n"));
    golden("reply_locator_status", &record);
}

// libghostty-vt 1.0.2: with mode 2027, a skin tone makes an emoji that is text by default two cells wide.
#[test]
fn a_skin_tone_after_a_text_style_emoji_takes_these_cells() {
    let mut e = engine(20, 3);
    e.feed(b"\x1b[?2027h");
    e.feed("\u{261d}\u{1f3fd}x".as_bytes());
    e.feed(b"\x1b[6n");
    let reply = e.take_replies();
    let record = format!("cursor report {}\n{}", common::ascii(&reply), cells_of(&mut e, 0, 5));
    golden("skin_tone_after_a_text_style_emoji", record.as_bytes());
}

/// A prompt, a command and two lines of its output, marked the way a shell integration marks them.
const RUNNING_COMMAND: &[u8] = b"\x1b]133;A\x07$ \x1b]133;B\x07make\r\n\x1b]133;C\x07out one\r\nout two\r\n";

fn erase_screen_after(setup: &[u8]) -> String {
    let mut e = engine(20, 6);
    e.feed(setup);
    let before = state_of(&mut e);
    e.feed(b"\x1b[H\x1b[2J");
    format!("before: {before}after: {}", state_of(&mut e))
}

#[test]
fn erasing_the_screen_while_a_command_runs_leaves_this_history() {
    golden("erase_screen_while_a_command_runs", erase_screen_after(RUNNING_COMMAND).as_bytes());
}

// libghostty-vt 1.1.0: erase display (ED 2) no longer pushes the screen into the history while a command runs, even
// when the prompt's row is the last one written, as it is right after `tput clear` or `clear`.
#[test]
fn erasing_the_screen_right_after_a_command_line_leaves_this_history() {
    let mut setup = b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07keep me\r\n\x1b]133;D;0\x07".to_vec();
    setup.extend_from_slice(b"\x1b]133;A\x07$ \x1b]133;B\x07tput clear\r\n\x1b]133;C\x07");
    golden("erase_screen_right_after_a_command_line", erase_screen_after(&setup).as_bytes());
}

#[test]
fn erasing_the_screen_at_a_prompt_leaves_this_history() {
    let mut setup = RUNNING_COMMAND.to_vec();
    setup.extend_from_slice(b"\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07");
    golden("erase_screen_at_a_prompt", erase_screen_after(&setup).as_bytes());
}

// libghostty-vt 1.1.0: a prompt mark (OSC 133;A) at column 0 ends the soft wrap of the row above it.
#[test]
fn a_prompt_mark_at_the_first_column_after_a_wrap_copies_these_rows() {
    let record = [&b""[..], &b"\x1b]133;A\x07"[..]].map(|mark| {
        let mut e = engine(20, 5);
        // Twenty-one characters leave one on the second row; the carriage return puts the cursor at its first column.
        e.feed(b"abcdefghijklmnopqrstu\r");
        e.feed(mark);
        let first = copied(&mut e, 0, 0, SelectMode::Line);
        let second = copied(&mut e, 0, 1, SelectMode::Line);
        format!("mark {}: {first:?} then {second:?}", common::ascii(mark))
    });
    golden("prompt_mark_after_a_wrap", record.join("\n").as_bytes());
}

// libghostty-vt 1.1.0: with redraw=last, a column resize clears every row of a wrapped command line, not one.
#[test]
fn two_quick_resizes_at_a_wrapped_command_line_redraw_like_this() {
    // The mark before the prompt; with one, the mark that ends the prompt follows it, as a shell integration sends them.
    let marks: [&[u8]; 3] = [b"", b"\x1b]133;A\x07", b"\x1b]133;A;redraw=last\x07"];
    let record = marks.map(|mark| {
        let mut e = engine(20, 6);
        e.feed(b"old output\r\n");
        e.feed(mark);
        e.feed(b"$ ");
        if !mark.is_empty() {
            e.feed(b"\x1b]133;B\x07");
        }
        e.feed(b"echo abcdefghijklmnopqrstuvwxyz0123");
        e.resize(15, 6, (0, 0)).expect("resize");
        e.resize(25, 6, (0, 0)).expect("resize");
        format!("mark {}: {}", common::ascii(mark), state_of(&mut e))
    });
    golden("two_resizes_at_a_wrapped_command_line", record.join("\n").as_bytes());
}
