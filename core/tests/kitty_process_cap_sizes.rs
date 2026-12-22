#![cfg(feature = "ghostty")]
// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The process cap at the default image limit and above it: ordinary use is not refused.
//!
//! A test program of its own: the process cap follows the largest limit any engine of the process was made with and never
//! goes down, so these cases cannot share a program with the floods of `kitty_process_cap.rs`. It holds one test for the
//! same reason: the order of its parts matters.

mod kitty_support;

use holzwave_core::images::{DEFAULT_IMAGE_BYTES, image_memory_cap, process_image_memory};
use holzwave_core::{GhosttyEngine, TerminalEngine};
use kitty_support::*;

const MIB: usize = 1024 * 1024;

fn engine(limit: u64) -> GhosttyEngine {
    let mut engine = GhosttyEngine::with_image_limit(80, 24, 1000, limit).expect("engine");
    engine.resize(80, 24, (8, 16)).expect("resize");
    engine
}

/// A square picture of `side` pixels as a stored transmission in chunks.
fn picture(id: u32, side: u32) -> Vec<u8> {
    let rgba = vec![7u8; (side * side) as usize * 4];
    chunked(&format!("a=t,f=32,s={side},v={side},i={id}"), &rgba, CHUNK_CHARS).concat()
}

fn feed(engine: &mut GhosttyEngine, bytes: &[u8]) -> usize {
    let mut errors = 0;
    for slice in bytes.chunks(64 * 1024) {
        engine.feed(slice);
        errors += engine.take_replies().windows(2).filter(|w| w == b";E").count();
    }
    errors
}

#[test]
fn ordinary_use_at_the_default_and_a_raised_setting_are_not_refused() {
    // 4096 by 4096 pixels are exactly the default limit of 64 MiB.
    let full = picture(1, 4096);
    assert_eq!(4096 * 4096 * 4, DEFAULT_IMAGE_BYTES as usize);

    let mut panes: Vec<_> = (0..4).map(|_| engine(DEFAULT_IMAGE_BYTES)).collect();
    assert_eq!(process_image_memory().cap, 384 * MIB);
    for (n, pane) in panes.iter_mut().enumerate() {
        assert_eq!(feed(pane, &full), 0, "pane {n} was refused");
        assert!(pane.image_generation(1).is_some(), "pane {n} did not store its picture");
        let (own, process) = (pane.image_memory(), process_image_memory());
        println!("pane {n}: live {}, peak {}, process live {}, process peak {}", own.live, own.peak, process.live, process.peak);
        assert_eq!((own.refused, own.relieved, process.refused), (0, 0, 0));
    }

    // A fifth picture of the full limit does not fit: an error reply, and the pane that sent it goes on.
    let mut fifth = engine(DEFAULT_IMAGE_BYTES);
    assert!(feed(&mut fifth, &full) > 0, "the program was not told");
    assert!(fifth.image_generation(1).is_none());
    assert!(process_image_memory().refused > 0);
    let own = fifth.image_memory();
    assert!(own.refused > 0 && own.peak < own.cap, "it was the process that refused, not the pane's own cap: {own:?}");
    assert!(own.relieved > 0 && own.live < MIB, "what had arrived of the refused picture is still held: {own:?}");
    assert_eq!(feed(&mut fifth, &picture(2, 512)), 0);
    assert!(fifth.image_generation(2).is_some(), "the pane that was refused keeps working");

    // The other four keep their pictures when they print after that refusal: each is within its share of five.
    for (n, pane) in panes.iter_mut().enumerate() {
        pane.feed(b"prompt\r\n");
        assert_eq!(pane.image_memory().relieved, 0, "pane {n} dropped its picture");
        assert!(pane.image_generation(1).is_some(), "pane {n} lost its picture");
    }
    drop((panes, fifth));
    assert_eq!((process_image_memory().live, process_image_memory().engines), (0, 0));

    // A setting above the default raises the cap: five times 256 MiB plus 64 MiB.
    let mut small = engine(16 * MIB as u64);
    let mut large = engine(256 * MIB as u64);
    assert_eq!(process_image_memory().cap, (5 * 256 + 64) * MIB);
    let refused = process_image_memory().refused;
    // 7 240 by 7 240 pixels are 200 MiB.
    assert_eq!(feed(&mut large, &picture(3, 7240)), 0, "the process cap refused a picture inside the raised limit");
    assert!(large.image_generation(3).is_some());
    // The pane with the small limit keeps its own bounds under the raised process cap: its cap is unchanged and the
    // picture of 64 MiB, four times its limit, is refused there.
    assert!(feed(&mut small, &picture(4, 4096)) > 0, "the program was not told");
    assert!(small.image_generation(4).is_none());
    let own = small.image_memory();
    assert_eq!(own.cap, image_memory_cap(16 * MIB as u64));
    assert!(own.peak <= own.cap, "{own:?}");
    assert_eq!(process_image_memory().refused, refused, "the process cap had room");
    drop((small, large));
    assert_eq!((process_image_memory().live, process_image_memory().engines), (0, 0));
}
