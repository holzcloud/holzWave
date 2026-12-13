#![cfg(feature = "ghostty")]
// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The engine that is linked is the one `packaging/engine/pin.txt` names: its version and its optimize mode, as the
//! library itself reports them. A system library picked up by accident, or a build in another mode, fails here.

use holzwave_core::GhosttyEngine;
use libghostty_vt::build_info;

const PIN: &str = include_str!("../../packaging/engine/pin.txt");

/// The value of `key=` in the pin file.
fn pinned(key: &str) -> &'static str {
    PIN.lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
        .unwrap_or_else(|| panic!("packaging/engine/pin.txt has no {key}="))
}

#[test]
fn the_linked_engine_is_the_pinned_version_and_optimize_mode() {
    // First: creating an engine installs the PNG decoder, which the binding refuses after any other library call.
    let _engine = GhosttyEngine::new(10, 2, 1).expect("engine");

    let version = build_info::version_string().to_str().expect("a version that is text");
    assert_eq!(
        version,
        pinned("version"),
        "the linked libghostty-vt is {version}, packaging/engine/pin.txt names {}",
        pinned("version")
    );

    let mode = format!("{:?}", build_info::optimize_mode().expect("optimize mode"));
    assert_eq!(
        mode,
        pinned("optimize"),
        "the linked libghostty-vt was built in {mode}, packaging/engine/pin.txt names {}",
        pinned("optimize")
    );
}
