// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
#![cfg(feature = "ghostty")]

//! The engine hands out a terminal only when the PNG decoder that is installed is its own bounded one. The hook is
//! process-wide and can be set once, so this is a test binary of its own with exactly one test: a second test could make
//! an engine first and set the hook.
//!
//! What this cannot prove: the pinned binding says it refuses to install a decoder after the library was used, but it
//! drops that error and installs anyway. The only refusal it really makes is of a second decoder, which is the case
//! tested here. The engine installs before its first terminal in any case.

use holzwave_core::GhosttyEngine;
use libghostty_vt::sys::{PNG_DECODER, RustPngDecoder};

/// Trap: the PNG decoder hook. Another decoder installed first stays, with none of the engine's bounds. The engine must
/// then fail loudly and not hand out a terminal that decodes without them.
#[test]
fn an_engine_is_refused_when_another_png_decoder_was_installed_first() {
    static UNBOUNDED: RustPngDecoder = RustPngDecoder::new();
    PNG_DECODER.install(&UNBOUNDED).expect("the first decoder of this process");
    let Err(error) = GhosttyEngine::new(10, 2, 1) else {
        panic!("an engine was made although its PNG decoder could not be installed");
    };
    assert!(
        error.to_string().contains("the PNG decoder could not be installed"),
        "refused for another reason: {error}"
    );
}
