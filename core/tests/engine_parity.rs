// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! What the terminal does today, pinned byte for byte, so that an engine upgrade can be judged case by case.
//!
//! The goldens in `core/tests/fixtures/engine_parity/` were written by the engine before the upgrade. A mismatch is
//! either a regression to fix or an upstream change to record: read the difference first, and rewrite a golden
//! (`UPDATE_FIXTURES=1`) only once the change is a wanted one.
//!
//! The engine is driven through the [`TerminalEngine`] trait only, so this file compiles against every binding of the
//! terminal library. Inputs are short and fixed: no clock and no randomness.
#![cfg(feature = "ghostty")]

mod common;

use std::path::PathBuf;

use common::engine;
use holzwave_core::TerminalEngine;
use holzwave_core::engine::{SelectMode, SelectOp};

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
